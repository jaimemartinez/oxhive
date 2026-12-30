#!/usr/bin/env python3
"""Trials of a node that the image installed on two drives, that are a mirror.

    sudo packaging/iso/trial_mirror.py --image oxhive.iso --hash-with target/release/oxhive-vm --work DIR CASE...

    bios, uefi, secure   it is installed on two, and starts with both, with any one alone, and with both again
    kinds     drives of many kinds and sizes together, those that cannot go together, and one that does not keep what it is given
    pulled    one is pulled out while a machine is on and something is being written, comes back, and then the other one breaks
    cut       the plug is pulled many times in the middle of writing
    start     the power goes in each moment of the change of what the drives start with
    replace   a new drive from the page, with the plug pulled in the middle, and those that cannot be taken
    page      the same pressed in the page by a browser, which leaves the pictures of the guide
    apart     both are used one without the other
    busy      how much what is being written notices that a drive is being filled, or both compared
    bad       sectors that cannot be read: with both drives, and while the new one is filled
    second    installed with one drive, it gets the second one from the page
    packages  the packages of the system change, with its kernel
    differs   both are not the same: it is found, told and corrected

It needs the same as trial.py. Only for a computer that is thrown away after."""
import argparse, contextlib, hashlib, json, os, random, re, secrets, subprocess, sys, time

sys.dont_write_bytecode = True
import trial as t
from trial import GIB, Broke, sh, wait

SAY = "/usr/lib/oxhive/oxhive-mirror state --json"
TWO = ("DISK1", "DISK2")


# The node that is on now.
ON = []
WHY = f"""timeout 60 {SAY}; cat /proc/mdstat; for p in $(pgrep oxhive-mirror); do cat /proc/$p/task/*/stack; done 2>/dev/null | head -40
journalctl -b --no-pager -o short-monotonic | grep -iE 'mirror|md0|raid|I/O error|blocked for' | tail -50 | cut -c1-300"""


def check(good, *what):
    if not t.check(good, *what) and ON and ON[-1].alive():
        # What cannot be known afterwards. Once for each start: the next ones often come from the first.
        m = ON.pop()
        with contextlib.suppress(Exception):
            print("\n".join("    | " + l for l in m.run(WHY, 200)[1].splitlines()), flush=True)
    return bool(good)


class Node(t.Machine):
    """A node on a mirror, with root at its console."""

    def comes(self, what, seconds=400):
        """It started, and asked nobody anything."""
        began = time.time()
        if check(self.login(seconds) and self.root(), self.name, what, f"{time.time() - began:.0f} s"):
            self.login(120)
            # What the kernel says would be mixed with what a command answers.
            self.run("dmesg -n 1")
            return True
        t.tail(self, 80)
        return False

    def says(self, command, seconds=120):
        e, said = self.run(command, seconds)
        if e:
            raise Broke(f"{self.name}: {command}: {said[-500:]}")
        return said

    def mirror(self):
        # It fails if a person has something to do, and that is no fault of the trial.
        said = self.run(SAY, 120)[1]
        try:
            return json.loads(said)
        except ValueError:
            raise Broke(f"{self.name}: the mirror does not say how it is: {said[-500:]}") from None

    def how(self):
        """{serial number: how it is}, and the kinds of what it says."""
        s = self.mirror()
        return {h["serial"]: h["how"] for h in s["halves"]}, [w["what"] for w in s["says"]], s

    def until_safe(self, seconds=1500):
        s = wait(lambda: (x := self.mirror())["safe"] and not x["work"] and x, seconds, 3)
        return s or self.mirror()

    # ---- as the page does it ----

    def seen(self):
        s, v = self.api("GET", "/drives/mirror", seconds=60)
        if s != 200 or v.get("state") != "ok":
            raise Broke(f"{self.name}: the page does not show the mirror: {s} {str(v)[:300]}")
        return v["data"]

    def other(self, serial, seconds=60):
        """A drive that is not of the mirror, as the page shows it."""
        o = wait(lambda: next((o for o in self.seen()["others"] if o["serial"] == serial), None), seconds, 2)
        if not o:
            raise Broke(f"{self.name}: the page does not show the drive {serial}")
        return o

    def put(self, serial, words=None, old=None):
        o = self.other(serial)
        asked = {None: "", "serial": serial[-4:], "size": o["written"]}[o["asks_for"]]
        return self.api("POST", "/drives/mirror/put", {"id": o["id"], "seal": o["seal"], "words": asked if words is None else words, "old": old}, seconds=90)

    def filled(self, seconds=1800):
        """Until the change of a drive ends: how it ended."""
        def over():
            with contextlib.suppress(Broke):
                s = self.seen()
                return s["change"] and s["change"]["ended"] and s
        return wait(over, seconds, 3) or self.seen()

    def alert(self, what, seconds=180, there=True):
        """The alert about it, once it is there; or None, once it is gone."""
        def now():
            s, v = self.api("GET", "/alerts")
            return next((a for a in (v.get("data") or {}).get("alerts", []) if a["key"].startswith(f"mirror:{what}")), None) if s == 200 else False
        if there:
            return wait(now, seconds, 3)
        return wait(lambda: now() is None, seconds, 3)

    def begins_machine(self, id_=101):
        good, v = self.task("POST", "/vms", {"id": id_, "settings": {"name": "small", "cores": 1, "memory_mib": 256}, "disks": [{"size_gib": 1}]})
        good = good and self.task("POST", f"/vms/{id_}/power/start")[0]
        check(good, self.name, "a machine is on", "" if good else v)
        return good

    def on(self, id_=101):
        return self.api("GET", f"/vms/{id_}")[1].get("status") == "running"

    def off(self):
        self.qmp("system_powerdown")
        if not check(self.ended(240), self.name, "it turns off in order"):
            t.tail(self)
        self.cut()


@contextlib.contextmanager
def node(name, disks, firmware, vars_, **more):
    m = Node(name, disks, firmware, vars_=vars_, **more)
    ON.append(m)
    try:
        yield m
    finally:
        ON.clear()
        if m.alive():
            m.cut()


def pair(name, firmware, a="sata", b="sata", sizes=(24 * GIB, 24 * GIB), more=""):
    """Two drives with a node installed on both: [(file, serial number, how)] and the file of what its firmware keeps, or None."""
    disks = [(t.disk(f"{name}-{n}", size), serial, how) for n, (size, serial, how) in enumerate(zip(sizes, TWO, (a, b)))]
    if not t.installs(name, disks, firmware, drive=TWO, more=t.as_root() + more):
        return None
    return disks, disks[0][0] + ".vars"


WRITE = """import hashlib, os, random, sys
at, seed, size = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]) << 20
r, h = random.Random(seed), hashlib.sha256()
with open(at, "wb") as f:
    for _ in range(size >> 20):
        b = r.randbytes(1 << 20)
        h.update(b)
        f.write(b)
    f.flush()
    os.fsync(f.fileno())
print(h.hexdigest())"""


def writes(m, name, mib=200):
    """Something that has to be there later: its sum."""
    m.says(f"cat >/root/write.py <<'E'\n{WRITE}\nE")
    return hash_in(m.says(f"python3 /root/write.py /var/lib/oxhive/{name} {random.randrange(1 << 30)} {mib}", 300))


def hash_in(said):
    """The kernel writes in the same console."""
    found = re.findall(r"\b[0-9a-f]{64}\b", said)
    if len(found) != 1:
        raise Broke(f"there is no sum in: {said[-500:]}")
    return found[0]


def has(m, name, sum_):
    """From the drives, and not from the memory."""
    said = m.run(f"echo 4 >/proc/sys/vm/drop_caches; echo 3 >/proc/sys/vm/drop_caches; sha256sum </var/lib/oxhive/{name}", 300)[1]
    if sum_ in said:
        return True
    print(f"     {name}: {sum_} was written, and now it says {said[-500:]}", flush=True)
    return False


def start_is_whole(m):
    said = m.run("/usr/lib/oxhive/oxhive-mirror start --look --whole", 300)
    return said[0] == 0, said[1]


def each_alone(firmware):
    """The usual faults of others are here: the second drive has no loader, or no entry, or the node waits for somebody at the console."""
    made = pair(firmware, firmware)
    if not made:
        return
    disks, vars_ = made
    for n, d in enumerate(disks):
        t.inside(f"{firmware}-half-{n + 1}", d[0])
        t.nowhere(f"{firmware}-half-{n + 1}", d[0])
    with node(f"{firmware}-both", disks, firmware, vars_, order=False) as m:
        if not m.comes("it starts with both"):
            return
        how, says, s = m.how()
        check(how == {"DISK1": "good", "DISK2": "good"}, m.name, "both are of the mirror", how, says)
        s = m.until_safe()
        check(s["safe"] and not s["says"], m.name, "it says that it is safe", json.dumps(s)[:1500])
        good, said = start_is_whole(m)
        check(good, m.name, "both have the same to start with", said)
        if firmware != "bios":
            said = m.run("efibootmgr")[1]
            check(len(re.findall(r"^Boot\d{4}\*? Oxhive on ", said, re.M)) == 2, m.name, "the firmware has an entry for each one", said)
        kept = writes(m, "both")
        m.off()
    news = ''
    for n, d in enumerate(disks):
        other = disks[1 - n]
        with node(f"{firmware}-only-{d[1]}", [d], firmware, vars_, order=False) as m:
            if not m.comes("it starts with this one alone, and asks nobody"):
                return
            how, says, _ = m.how()
            check(how == {d[1]: "good", other[1]: "gone"} and "gone" in says, m.name, "it says that the other one is not there", how, says)
            check(has(m, "both", kept), m.name, "what was written with both is there")
            if n == 0:
                news = writes(m, "alone", 50)
            else:
                check(has(m, "alone", news), m.name, "and what was written while this one was away")
            m.off()
        if n == 0:
            # The other one comes back: what was written meanwhile goes to it, and never the other way round.
            with node(f"{firmware}-back", disks, firmware, vars_, order=False) as m:
                if not m.comes("it starts with both again"):
                    return
                s = m.until_safe()
                check(s["safe"], m.name, "the one that was away is brought up to date by itself", json.dumps(s)[:800])
                check(has(m, "alone", news), m.name, "what was written without it is there")
                m.off()
    for n, d in enumerate(disks):
        os.remove(d[0])



SET = 24 * GIB


def start_with(name, disks, firmware, vars_=None, sums=(), **more):
    """It starts with those drives, and has what was written: [(name, sum)]."""
    with node(name, disks, firmware, vars_, order=False, **more) as m:
        if not m.comes("it starts, and asks nobody"):
            return False
        good = all([check(has(m, *x), m.name, f"{x[0]} is as it was written") for x in sums])
        m.off()
        return good


def kinds():
    for name, firmware, a, b, sizes in (("bios-mixed", "bios", "sas", "sata", (24 * GIB, 24 * GIB)), ("uefi-nvme-4k", "uefi", "nvme4k", "nvme4k", (24 * GIB, 24 * GIB)),
                                        ("secure-mixed", "secure", "nvme", "virtio", (24 * GIB, int(23.9 * GIB))), ("uefi-larger", "uefi", "sata", "nvme", (17 * GIB, 30 * GIB))):
        made = pair(name, firmware, a, b, sizes)
        if not made:
            continue
        disks, vars_ = made
        with node(f"{name}-both", disks, firmware, vars_, order=False) as m:
            if m.comes("it starts with both"):
                s = m.until_safe()
                check(s["safe"] and not s["says"], m.name, "it is safe", json.dumps(s["says"]))
                sum_ = writes(m, "kinds", 50)
                m.off()
                for d in disks:
                    if d[2] == "sas":
                        # The firmware of QEMU does not see SAS drives, and with that card SeaBIOS does not start even a kernel that it is handed.
                        start_with(f"{name}-{d[1]}", [d], "uefi", None, [("kinds", sum_)], kernel=t.starts_with(f"{name}-{d[1]}", d[0], 512))
                    else:
                        start_with(f"{name}-{d[1]}", [d], firmware, vars_, [("kinds", sum_)])
        for d in disks:
            os.remove(d[0])
    # Those that cannot go together, and that nothing is written to any of them.
    empty = [(t.disk("no-a"), "DISK1", "nvme"), (t.disk("no-b"), "DISK2", "nvme4k")]
    before = [t.digest(d[0]) for d in empty]
    for name, disks, drive, why in (("sectors", empty, TWO, "sector"), ("same", empty, ("DISK1", "DISK1"), "twice"), ("small", [empty[0], (t.disk("no-c", 10 * GIB), "DISK2")], TWO, "small")):
        m = t.Machine(f"no-{name}", disks, "uefi", image=t.IMAGE, answers=t.answers(drive=drive))
        r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 400)
        time.sleep(1)
        said = (re.findall(r"stopped: (.*)", m.text()) or [""])[0]
        check(r == "OXHIVE-INSTALL stopped" and why in said and "Erasing" not in m.text(), "kinds", f"it is refused: {name}", said or r)
        m.cut()
    check([t.digest(d[0]) for d in empty] == before, "kinds", "nothing was written to them")
    # The second one has something on it: without saying so it is not erased.
    t.put(empty[1][0], 1 << 20)
    full = t.disk("no-full")
    sh("mkfs.ext4", "-q", "-F", "-L", "photos", full)
    was = t.digest(full)
    disks = [(empty[0][0], "DISK1"), (full, "DISK2")]
    m = t.Machine("no-full", disks, "uefi", image=t.IMAGE, answers=t.answers(drive=TWO))
    r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 400)
    time.sleep(1)
    check(r == "OXHIVE-INSTALL stopped" and t.digest(full) == was, "kinds", "a second drive with something on it is not touched without saying it", (re.findall(r"stopped: (.*)", m.text()) or [""])[0])
    m.cut()
    # One that says 24 GiB and has 6.
    d = t.Made("mirror-lies", t.disk("lying"), (6 * GIB, t.WHOLE), (18 * GIB, "zero"))
    m = t.Machine("no-lying", [(t.disk("no-a"), "DISK1"), (d.path, "DISK2")], "uefi", image=t.IMAGE, answers=t.answers(drive=TWO, erase=True))
    r = m.until(["OXHIVE-INSTALL done", "OXHIVE-INSTALL stopped"], 1200)
    time.sleep(1)
    said = (re.findall(r"stopped: (.*)", m.text()) or [""])[0]
    check(r == "OXHIVE-INSTALL stopped" and ("did not keep" in said or "cannot be" in said), "kinds", "a second drive that does not keep what it is given", said or r)
    m.cut()
    d.gone()


# It writes without end, and says each piece that is already on the drive.
WRITER = """import hashlib, os, sys
f, n = os.open("/var/lib/oxhive/stream", os.O_RDWR | os.O_CREAT, 0o600), 0
said = open("/var/lib/oxhive/stream.said", "a")
while True:
    b = hashlib.sha256(str(n).encode()).digest() * 2048
    os.pwrite(f, b, (n % 4096) * len(b))
    os.fdatasync(f)
    print(n, file=said, flush=True)
    os.fdatasync(said.fileno())
    n += 1"""
READER = """import hashlib, os
said = [int(x) for x in open("/var/lib/oxhive/stream.said", errors="replace").read().split("\\n")[:-1] if x.isdigit()]
f, last, bad = os.open("/var/lib/oxhive/stream", os.O_RDONLY), max(said, default=-1), 0
for at in range(min(last + 1, 4096)):
    # The last one that went there. The one after the last that was said may be halfway.
    n = last - (last - at) % 4096
    b = os.pread(f, 65536, at * 65536)
    if b != hashlib.sha256(str(n).encode()).digest() * 2048 and at != (last + 1) % 4096:
        bad += 1
print(last + 1, bad)"""


def stream(m):
    m.says(f"cat >/root/writer.py <<'E'\n{WRITER}\nE\ncat >/root/reader.py <<'E'\n{READER}\nE\nsync")
    m.says("rm -f /var/lib/oxhive/stream*; systemd-run -q --unit=writer python3 /root/writer.py")


def stream_is(m, what):
    said = m.says("systemctl stop writer 2>/dev/null; echo 4 >/proc/sys/vm/drop_caches; echo 3 >/proc/sys/vm/drop_caches; python3 /root/reader.py", 300).split()
    return check(len(said) == 2 and int(said[0]) > 0 and said[1] == "0", m.name, what, f"{said[0]} pieces, {said[-1]} are not as they were written")


def same(m):
    """Both drives are compared from end to end."""
    s = m.until_safe()
    if not check(s["safe"], m.name, "both have everything", json.dumps(s)[:600]):
        return False
    before = s["check"]["last"] or 0
    m.api("POST", "/drives/mirror/pace", {"fast": True})
    s, v = m.api("POST", "/drives/mirror/check", {"on": True})
    check(s == 204, m.name, "both are compared", v)
    s = wait(lambda: (x := m.mirror())["check"]["last"] and x["check"]["last"] > before and not x["work"] and x, 1500, 3) or m.mirror()
    m.api("POST", "/drives/mirror/pace", {"fast": False})
    return check((s["check"]["last"] or 0) > before and s["check"]["found"] == 0, m.name, "they are the same from end to end", s["check"])


def pulled():
    made = pair("pulled", "uefi", "scsi", "scsi")
    if not made:
        return
    disks, vars_ = made
    # The first one can be broken later, without taking it out.
    first = t.Made("mirror-first", disks[0][0], (SET, t.WHOLE))
    now = [(first.path, "DISK1", "scsi"), disks[1]]
    with node("pulled-on", now, "uefi", vars_) as m:
        if not m.comes("it starts with both"):
            return
        m.until_safe()
        m.begins_machine()
        stream(m)
        time.sleep(10)
        m.takes("disk1")
        a = m.alert("gone")
        check(a and a["critical"] and "DISK2" in a["detail"] and "DISK1" not in a["detail"], m.name, "it is told that one is not there, and which one", a and a["detail"])
        check(m.on(), m.name, "the machine is still on")
        n = int(m.says("tail -n 1 /var/lib/oxhive/stream.said"))
        time.sleep(5)
        check(int(m.says("tail -n 1 /var/lib/oxhive/stream.said")) > n, m.name, "what was being written goes on")
        m.connects(disks[1][0], "DISK2")
        s = m.until_safe(600)
        check(s["safe"], m.name, "it is connected again, and it is brought up to date by itself", json.dumps(s)[:800])
        check(m.alert("gone", there=False), m.name, "the alert ends")
        # Now the one that it started from, that stays there and answers with errors.
        first.becomes((SET, "error"))
        a = m.alert("gone")
        check(a and "DISK1" in a["detail"], m.name, "the other one breaks, and it is told", a and a["detail"])
        check(m.on(), m.name, "the machine is still on")
        stream_is(m, "nothing of what was written is lost")
        sum_ = writes(m, "after", 50)
        m.cut()
    with node("pulled-after", [disks[1]], "uefi", vars_, order=False) as m:
        if m.comes("after the plug is pulled, it starts with the one that is left"):
            check(has(m, "after", sum_), m.name, "with everything")
            m.off()
    first.gone()


def cut():
    made = pair("cut", "uefi")
    if not made:
        return
    disks, vars_ = made
    for n in range(8):
        with node(f"cut-{n}", disks, "uefi", vars_) as m:
            if not m.comes("it starts after the plug was pulled" if n else "it starts"):
                return
            if n:
                stream_is(m, "everything that was said to be on the drive is there")
            stream(m)
            after = random.uniform(3, 25)
            time.sleep(after)
            m.cut()
            print(f"     the plug was pulled {after:.0f} s after it began to write", flush=True)
    with node("cut-last", disks, "uefi", vars_) as m:
        if m.comes("it starts"):
            stream_is(m, "everything that was said to be on the drive is there")
            same(m)
            good, said = start_is_whole(m)
            check(good, m.name, "both have the same to start with", said)
            m.off()
    for d in disks:
        start_with(f"cut-only-{d[1]}", [d], "uefi", vars_)


@contextlib.contextmanager
def only_start(path):
    """The partition of a drive to start from, as it is."""
    loop, at = sh("losetup", "--find", "--show", "-P", "--read-only", path), f"{t.WORK}/mnt-only"
    os.makedirs(at, exist_ok=True)
    try:
        sh("udevadm", "settle")
        sh("mount", "-t", "vfat", "-o", "ro", f"{loop}p2", at)
        yield at
    finally:
        subprocess.run(["umount", at], stderr=subprocess.DEVNULL)
        sh("losetup", "-d", loop)


def loaders(at):
    out = {}
    for root, _, files in os.walk(f"{at}/EFI"):
        for f in files:
            # One that a cut left halfway has another name, and nobody starts it.
            if not f.lower().endswith(".new"):
                try:
                    out[os.path.relpath(f"{root}/{f}", at)] = t.digest(f"{root}/{f}")
                except OSError as e:
                    out[os.path.relpath(f"{root}/{f}", at)] = str(e)
    return out


def can_start(at, known):
    """What is missing or halfway in it, or None. `known`: what each loader was before and after."""
    try:
        text, _ = t.menu_of(at)
    except (OSError, KeyError, ValueError) as e:
        return f"there is no menu: {e!r}"
    ids = set(re.findall(r"^\s*oxhive_start '([^']+)'", text, re.M))
    if not ids:
        return "the menu has nothing"
    for id_ in ids:
        try:
            sums = b"".join(bytes.fromhex(t.digest(f"{at}/oxhive/k/{id_}/{f}")) for f in ("vmlinuz", "initrd"))
        except OSError as e:
            return f"{id_}: {e}"
        if hashlib.sha256(sums).hexdigest()[:12] != id_.rsplit("-", 1)[1]:
            return f"{id_} is not whole"
    now = loaders(at)
    for f in known[0].keys() | now.keys():
        if now.get(f) not in {k.get(f) for k in known}:
            return f"{f} is not whole"
    return None


CHANGE = """set -e
sed -i 's/^GRUB_CMDLINE_LINUX=.*/GRUB_CMDLINE_LINUX="console=ttyS0,115200 console=tty0 trial=changed"/' /etc/default/grub.d/oxhive.cfg
v=$(uname -r); cp /boot/vmlinuz-$v /boot/vmlinuz-0.0.1-trial; cp /boot/initrd.img-$v /boot/initrd.img-0.0.1-trial
python3 -c "
# Another date in its header: with something more at its end, shim does not take it, neither without Secure Boot.
import struct
f = open('/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed', 'r+b'); b = f.read(4096); at = struct.unpack_from('<I', b, 60)[0]
assert b[at:at + 4] == b'PE' + bytes(2); f.seek(at + 8); f.write(struct.pack('<I', 1))"
printf '\\0\\0\\0\\0' >>/usr/lib/grub/i386-pc/halt.mod
/usr/lib/oxhive/oxhive-mirror start
sync"""


def start():
    """Each drive alone has to start in any moment of the change. The power takes what it had not been told to keep."""
    for firmware in ("uefi", "bios"):
        made = pair(f"start-{firmware}", firmware)
        if not made:
            continue
        disks, vars_ = made
        with node(f"start-{firmware}-before", disks, firmware, vars_) as m:
            if not m.comes("it starts with both"):
                continue
            m.until_safe()
            m.off()
        one = f"start-{firmware}"
        base, to, log = f"{t.WORK}/start-base.img", f"{t.WORK}/start-to.img", f"{t.WORK}/start.written"
        sh("cp", "--sparse=always", disks[0][0], base)
        with only_start(base) as at:
            before = loaders(at)
        with node(f"{one}-change", disks, firmware, vars_, log=log) as m:
            if not m.comes("it starts with both"):
                continue
            m.until_safe()
            time.sleep(5)
            m.says("sync")
            begins = os.path.getsize(log)
            m.says(CHANGE, 400)
            ends = os.path.getsize(log)
            good, said = start_is_whole(m)
            check(good, m.name, "after the change both have the same", said)
            m.cut()
        with only_start(disks[0][0]) as at:
            known = before, loaders(at)
        check(firmware == "bios" or known[0] != known[1], one, "the loaders changed")
        w = t.Written(log)
        a, b, seed = w.until(begins), w.until(ends), secrets.randbits(32)
        flushes = [k + 1 for k in range(a, b) if w.all[k][3] & (w.FLUSH | w.FUA)]
        luck, done, whole, tried, was, begun = random.Random(seed), 0, 0, 0, None, 0
        print(f"     {b - a} writes, {len(flushes)} orders to keep them, seed {seed}", flush=True)
        moments = {a, b, *flushes, *(max(a, k - 1) for k in flushes), *(luck.randrange(a, b) for _ in range(20))}
        some = luck.choice(sorted(moments))
        for count in sorted(moments):
            done = t.after_power(w, base, done, count, to, luck)
            tried += 1
            with only_start(to) as at:
                bad, now = can_start(at, known), None
                if not bad:
                    now = t.menu_of(at)[1]["oxhive_life"]
            with open(to, "rb") as f:
                now = now, f.read(440)
            whole += not bad
            if bad:
                check(False, one, f"after {count - a} of {b - a} writes", bad)
            # To the end, the first time that it is another menu or another loader, and one more.
            if now != was or count == some:
                begun += 1
                kept_ = f"{t.WORK}/start.vars"
                if vars_ and firmware != "bios":
                    sh("cp", vars_, kept_)
                start_with(f"{one}-at-{count - a}", [(to, disks[0][1])], firmware, kept_)
            was = now
        check(whole == tried, one, f"in {whole} of {tried} moments there is a menu, and everything that it names is whole")
        check(begun > 2, one, "it was started before and after the change", begun)
        for f in (log, base, to, *(d[0] for d in disks)):
            os.remove(f)


def replace():
    name, firmware = "replace", "secure"
    made = pair(name, firmware, "scsi", "scsi")
    if not made:
        return
    disks, vars_ = made
    with node(f"{name}-before", disks, firmware, vars_) as m:
        if not m.comes("it starts with both"):
            return
        m.until_safe()
        kept = writes(m, "kept", 300)
        m.off()
    os.rename(disks[1][0], old := f"{t.WORK}/{name}-old.img")
    # A little smaller, as another one of the same size of its label can be.
    new, full = t.disk(f"{name}-new", 24 * GIB - 200 * 1000 * 1000), t.disk(f"{name}-full")
    sh("sfdisk", "-q", full, input="label: gpt\nsize=10G, type=L\n")
    loop = sh("losetup", "--find", "--show", "-P", full)
    sh("udevadm", "settle")
    sh("mkfs.ext4", "-q", "-L", "photos", f"{loop}p1")
    sh("losetup", "-d", loop)
    was, small, wrong = t.digest(full), t.disk(f"{name}-small", 20 * GIB), t.disk(f"{name}-sectors")
    others = [(full, "FULL1234", "scsi"), (small, "SMALL567", "scsi"), (wrong, "WRONG4K", "scsi4k")]
    with node(f"{name}-first", [disks[0], *others], firmware, vars_) as m:
        if not m.comes("it starts with one of its drives, and others that are not of it"):
            return
        m.begins_machine()
        o = {x["serial"]: x for x in m.seen()["others"]}
        check(o["FULL1234"]["refused"] == "" and o["FULL1234"]["asks_for"] == "serial" and "photos" in str(o["FULL1234"]["holds"]), m.name, "it is told what is on the one that is not empty", o["FULL1234"])
        check("small" in o["SMALL567"]["refused"] and "sectors" in o["WRONG4K"]["refused"], m.name, "why the others cannot be used", o["SMALL567"]["refused"], o["WRONG4K"]["refused"])
        for words, what in (("", "without its number"), ("9999", "with another number")):
            s, v = m.put("FULL1234", words=words)
            check(s == 409, m.name, f"the one that is not empty is not taken {what}", s, v)
        for serial in ("SMALL567", "WRONG4K"):
            s, v = m.put(serial)
            check(s == 409, m.name, f"{serial} is not taken", s, v)
        s, v = m.api("POST", "/drives/mirror/put", {"id": o["FULL1234"]["id"], "seal": "0" * 32, "words": "1234"}, seconds=90)
        check(s == 409, m.name, "one that is not as it was shown is not taken", s, v)
        s, v = m.api("POST", "/drives/mirror/out", {"id": m.seen()["halves"][0]["id"]}, seconds=60)
        check(s == 409, m.name, "the only one that has everything is not let go", s, v)
        check(m.on() and t.digest(full) == was, m.name, "nothing was written to it")
        m.connects(new, "NEW00001")
        # Slowly, so that there is time to pull the plug.
        s, v = m.put("NEW00001")
        check(s == 204, m.name, "the new one is put from the page", v)
        time.sleep(1.2)
        m.cut()
    # The plug, again and again, until it is whole.
    now = [disks[0], (new, "NEW00001", "scsi")]
    for n, after in enumerate((2, 15, 40)):
        with node(f"{name}-cut-{n}", now, firmware, vars_) as m:
            if not m.comes("it starts after the plug was pulled while it was filled"):
                return
            with contextlib.suppress(Broke):
                s = m.seen()
                print("     ", json.dumps({k: s[k] for k in ("change", "work", "safe")}), flush=True)
                if not s["safe"] and (not s["change"] or s["change"]["ended"]):
                    # It had not got to write that somebody asked for it.
                    x, v = m.put("NEW00001")
                    check(x == 204, m.name, "it is put again", v)
            time.sleep(after)
            m.cut()
    with node(f"{name}-end", now, firmware, vars_) as m:
        if not m.comes("it starts"):
            return
        a = m.alert("filling", 90)
        check(a and not a["critical"] and "%" in a["detail"] or m.seen()["safe"], m.name, "it is told how far it is", a and a["detail"])
        m.api("POST", "/drives/mirror/pace", {"fast": True})
        s = m.filled()
        check(s["safe"] and s["change"]["step"] == "done", m.name, "it goes on by itself to the end", json.dumps(s["change"]), s["says"])
        check({h["serial"] for h in s["halves"]} == {"DISK1", "NEW00001"}, m.name, "and the old one is no longer known", [h["serial"] for h in s["halves"]])
        said = m.run("efibootmgr -v")[1]
        check(len(re.findall(r"^Boot\d{4}\*? Oxhive on ", said, re.M)) == 2, m.name, "the firmware has one entry for each", said)
        later = writes(m, "later", 50)
        same(m)
        good, said = start_is_whole(m)
        check(good, m.name, "both have the same to start with", said)
        m.off()
    sums = [("kept", kept), ("later", later)]
    start_with(f"{name}-only-new", [now[1]], firmware, vars_, sums)
    # The one that was taken away comes back, in the place of nobody.
    with node(f"{name}-old-back", [now[0], now[1], (old, "DISK2", "scsi")], firmware, vars_, order=False) as m:
        if m.comes("it starts with the old one connected too"):
            # The new one was used alone just before.
            m.until_safe()
            how, says, s = m.how()
            check(how.get("DISK2") != "good" and how["DISK1"] == how["NEW00001"] == "good", m.name, "the old one is not used", how, says)
            check(has(m, "later", later), m.name, "with everything of the new ones")
            m.off()
    with node(f"{name}-old-first", [(old, "DISK2", "scsi"), now[1]], firmware, f"{t.WORK}/none.vars") as m:
        if m.comes("it starts by the old one, with a new one beside it, and a server that knows neither"):
            check(has(m, "later", later), m.name, "with what the new one has, and not with the old")
            m.off()
    # From the page, while the old one still works: never on one only.
    third = t.disk(f"{name}-third")
    with node(f"{name}-both", [now[0], now[1], (third, "THIRD001", "scsi")], firmware, vars_) as m:
        if not m.comes("it starts"):
            return
        check(m.until_safe()["safe"], m.name, "the one that was not there the last time is brought up to date by itself")
        stream(m)
        s, v = m.put("THIRD001")
        check(s == 409, m.name, "with two good ones it has to be said which one goes", s, v)
        s, v = m.put("THIRD001", old=next(h["id"] for h in m.seen()["halves"] if h["serial"] == "DISK1"))
        check(s == 204, m.name, "one that still works is changed", v)
        least = 2
        def over():
            nonlocal least
            x = m.mirror()
            least = min(least, sum(h["how"] == "good" for h in x["halves"]))
            return x["change"] and x["change"]["ended"] and x
        m.api("POST", "/drives/mirror/pace", {"fast": True})
        s = wait(over, 1500, 1)
        check(s and s["safe"] and s["change"]["step"] == "done" and least == 2, m.name, "and in no moment there was only one with everything", least, json.dumps(s and s["change"]))
        stream_is(m, "what was written meanwhile is right")
        m.off()
    start_with(f"{name}-only-third", [(third, "THIRD001", "scsi")], firmware, vars_, sums)
    # One that does not keep what it is given.
    lying = t.Made("mirror-lying", t.disk("lying"), (6 * GIB, t.WHOLE), (18 * GIB, "zero"))
    with node(f"{name}-lying", [now[1], (lying.path, "LIAR0001", "scsi")], firmware, vars_) as m:
        if m.comes("it starts"):
            s, v = m.put("LIAR0001")
            s = m.filled(300)
            check(not s["safe"] and s["change"] and s["change"]["step"] == "stopped" and "keep" in s["change"]["why"], m.name, "one that does not keep what it is given is not taken", s["change"])
            check(has(m, "later", later), m.name, "and the good one is as it was")
            m.off()
    lying.gone()


def page():
    """The same, pressed in the page by a browser: a drive fails, another one takes its place, and the node is safe again."""
    model, serials, third = ",model=Example SSD 480", ("SN20480A7F2", "SN20480B1C9"), "SN31177C40D"
    disks = [(t.disk(f"page-{n}"), x + model) for n, x in enumerate(serials)]
    if not t.installs("page", disks, "uefi", drive=serials, more=t.as_root()):
        return
    vars_ = disks[0][0] + ".vars"
    with node("page-before", disks, "uefi", vars_) as m:
        if not m.comes("it starts with both"):
            return
        m.until_safe()
        kept = writes(m, "kept", 100)
        m.off()
    new = t.disk("page-new")
    sh("sfdisk", "-q", new, input="label: gpt\nsize=10G, type=L\n")
    loop = sh("losetup", "--find", "--show", "-P", new)
    sh("udevadm", "settle")
    sh("mkfs.ext4", "-q", "-L", "photos", f"{loop}p1")
    sh("losetup", "-d", loop)
    now = [disks[0], (new, third + model)]
    # As a drive of a server, not as a file of this computer.
    with node("page-on", now, "uefi", vars_, limits="throttling.bps-total=300000000") as m:
        if not m.comes("it starts with one of its drives"):
            return
        m.begins_machine()
        here = os.path.dirname(os.path.abspath(__file__))
        r = subprocess.run(["node", f"{here}/../trial/mirror-page.mjs", serials[1], third], env=os.environ | {"PAGE": f"https://127.0.0.1:{m.port}", "PASSWORD": t.PASSWORD, "SHOTS": t.WORK}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=3600)
        print(r.stdout.replace(t.PASSWORD, "(password)"), flush=True)
        check(r.returncode == 0, m.name, "it is changed in the page to the end")
        s = m.until_safe()
        check(s["safe"] and not s["says"], m.name, "it is safe", s["says"])
        seen = m.api("GET", "/audit?limit=50")[1]
        check("mirror.put" in json.dumps(seen), m.name, "it is in the audit log", "" if "mirror.put" in json.dumps(seen) else json.dumps(seen)[:600])
        m.off()
    start_with("page-only-new", [now[1]], "uefi", vars_, [("kept", kept)])


def apart():
    made = pair("apart", "uefi", "scsi", "scsi")
    if not made:
        return
    disks, vars_ = made
    with node("apart-before", disks, "uefi", vars_) as m:
        if not m.comes("it starts with both"):
            return
        m.until_safe()
        m.off()
    sums = {}
    for d in disks:
        with node(f"apart-{d[1]}", [d], "uefi", vars_, order=False) as m:
            if not m.comes("it starts alone"):
                return
            sums[d[1]] = writes(m, f"of-{d[1]}", 50)
            time.sleep(5)
            m.off()
    untouched = t.digest(disks[0][0])
    for order in (disks, disks[::-1]):
        with node(f"apart-both-{order[0][1]}", order, "uefi", vars_) as m:
            if not m.comes(f"it starts with both, by {order[0][1]}"):
                return
            how, says, _ = m.how()
            check(how == {"DISK1": "apart", "DISK2": "good"} and "apart" in says, m.name, "it goes on with the one that was used last, and says it", how, says)
            check(has(m, "of-DISK2", sums["DISK2"]) and m.run("ls /var/lib/oxhive/of-DISK1")[0] != 0, m.name, "nothing of one is mixed with the other")
            a = m.alert("apart")
            check(a and a["critical"] and "DISK1" in a["detail"], m.name, "it is an alert", a and a["detail"])
            m.off()
        check(t.digest(disks[0][0]) == untouched, "apart", "nothing was written to the other one")
    with node("apart-again", disks, "uefi", vars_) as m:
        if not m.comes("it starts"):
            return
        o = m.other("DISK1")
        check(o["asks_for"] == "serial", m.name, "it is told that it has something", o["holds"])
        s, v = m.put("DISK1")
        check(s == 204, m.name, "it is put in the mirror again from the page", v)
        m.api("POST", "/drives/mirror/pace", {"fast": True})
        s = m.filled()
        check(s["safe"] and not s["says"], m.name, "and both are the same again", json.dumps(s["change"]), s["says"])
        same(m)
        m.off()
    start_with("apart-only-DISK1", [disks[0]], "uefi", vars_, [("of-DISK2", sums["DISK2"])])
    # Another installation where there was one, on both and then on one of them, with the other one connected.
    if t.installs("apart-new", disks, "uefi", drive=TWO, erase=True, more=t.as_root()):
        start_with("apart-new-both", disks, "uefi", vars_)
    if t.installs("apart-new-one", disks, "uefi", erase=True, more=t.as_root()):
        with node("apart-new-one-on", disks, "uefi", vars_) as m:
            if m.comes("it starts with one, and the other one of the mirror before is there"):
                s = m.seen()
                check(s["places"] == 1 and [h["serial"] for h in s["halves"]] == ["DISK1"], m.name, "and it is not of it", s["halves"])
                m.off()


# As a machine with a database: small ones, one at a time, that have to be on the drive before the next.
FEELS = """import mmap, os, random, sys, time
f = os.open("/var/lib/oxhive/feels", os.O_RDWR | os.O_CREAT | os.O_DIRECT, 0o600)
size = 1 << 30
b = mmap.mmap(-1, 1 << 20)
b.write(os.urandom(1 << 20))
if os.fstat(f).st_size < size:
    for k in range(size >> 20):
        os.pwrite(f, b, k << 20)
    os.fsync(f)
page, out = memoryview(b)[:4096], []
for what in ("read", "write"):
    took, end = [], time.monotonic() + float(sys.argv[1])
    while (at := time.monotonic()) < end:
        k = random.randrange(size >> 12) << 12
        if what == "read":
            os.preadv(f, [page], k)
        else:
            os.pwrite(f, page, k)
            os.fdatasync(f)
        took.append(time.monotonic() - at)
    took.sort()
    out.append(f"{what}: {len(took) / float(sys.argv[1]):.0f}/s, half in {took[len(took) // 2] * 1000:.2f} ms, 99 of 100 in {took[len(took) * 99 // 100] * 1000:.2f} ms, the longest {took[-1] * 1000:.0f} ms")
print(" | ".join(out))"""


def busy():
    for kind, limits in (("an SSD", "throttling.bps-total=450000000,throttling.iops-total=40000"), ("a hard disk", "throttling.bps-total=150000000,throttling.iops-total=180,throttling.iops-size=524288")):
        name = "busy-" + kind.split()[-1]
        made = pair(name, "uefi", "scsi", "scsi")
        if not made:
            return
        disks, vars_ = made
        # Without this QEMU says that it turns, and the copy goes at the pace of one that does.
        turns = {} if "disk" in kind else {"rotation_rate": 1}
        first = (disks[0][0], disks[0][1] + "".join(f",{k}={v}" for k, v in turns.items()), disks[0][2])
        with node(name, [first], "uefi", vars_, limits=limits) as m:
            if not m.comes("it starts with one"):
                return
            m.says(f"cat >/root/feels.py <<'E'\n{FEELS}\nE\npython3 /root/feels.py 1", 400)
            rows = [("nothing else", m.says("python3 /root/feels.py 30", 200))]
            new = t.disk(f"{name}-new")
            m.connects(new, "NEW00001", **turns)
            # The one that is connected later has no limit of its own: the other one sets the pace, as it is read.
            s, v = m.put("NEW00001")
            check(s == 204, m.name, "a new drive is put", v)
            wait(lambda: (m.mirror()["work"] or {}).get("doing") == "filling", 200, 1)
            time.sleep(10)
            for fast in (False, True):
                m.api("POST", "/drives/mirror/pace", {"fast": fast})
                time.sleep(8)
                w = m.mirror()["work"]
                felt = m.says("python3 /root/feels.py 20", 200)
                x = m.mirror()["work"]
                rows.append((f"filling, {'as fast as it can' if fast else 'without being noticed'}", felt))
                print(f"     {kind}: {'fast' if fast else 'slowly'}: {w and w['speed'] / 1e6:.0f} and {x and x['speed'] / 1e6:.0f} MB/s, with somebody writing" if w and x else "     it had ended", flush=True)
            m.api("POST", "/drives/mirror/pace", {"fast": False})
            time.sleep(10)
            w = m.mirror()["work"]
            print(f"     {kind}: slowly, with nobody writing: {w and round(w['speed'] / 1e6)} MB/s", flush=True)
            m.api("POST", "/drives/mirror/pace", {"fast": True})
            s = m.filled(2400)
            check(s["safe"], m.name, "it is filled", json.dumps(s["change"]))
            rows.append(("on two", m.says("python3 /root/feels.py 30", 200)))
            m.api("POST", "/drives/mirror/check", {"on": True})
            time.sleep(5)
            rows.append(("comparing", m.says("python3 /root/feels.py 30", 200)))
            for what, felt in rows:
                print(f"     {kind}, {what}: {felt}", flush=True)
            half = lambda text: [float(x) for x in re.findall(r"half in ([\d.]+)", text)]
            check(all(b < 3 * a + 2 for a, b in zip(half(rows[0][1]), half(rows[1][1]))), m.name, "what is written while a drive is filled waits little more", half(rows[0][1]), half(rows[1][1]))
            m.cut()
        for f in (disks[0][0], disks[1][0], new):
            os.remove(f)


def where(path, text):
    """The block of a drive that begins with that text."""
    want, found, at = text.encode(), [], 0
    with open(path, "rb", buffering=0) as f:
        size = f.seek(0, 2)
        while at < size:
            try:
                # Over the holes of the file.
                at = os.lseek(f.fileno(), at, os.SEEK_DATA) // 4096 * 4096
            except OSError:
                break
            b, k = os.pread(f.fileno(), 1 << 24, at), -1
            while (k := b.find(want, k + 1)) >= 0:
                if (at + k) % 4096 == 0:
                    found.append(at + k)
            at += 1 << 24
    if len(found) != 1:
        raise Broke(f"the place of a file is not found in the drive, or is not only one: {found}")
    return found[0]


LIST = r"""import errno, json, os, re, subprocess, time
def sh(*a, ok=False):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if r.returncode and not ok: raise SystemExit(' '.join(a) + ': ' + r.stdout)
    return r.returncode, r.stdout.strip()
def alone(dev):
    try: os.close(os.open(dev, os.O_WRONLY | os.O_EXCL))
    except OSError as e: return errno.errorcode[e.errno]
    return 'opened'
sh('modprobe', 'loop')
loops = []
for n in 'ab':
    with open('/root/half-' + n, 'wb') as f: f.truncate(200 << 20)
    loops.append(sh('losetup', '--find', '--show', '/root/half-' + n)[1])
good, new = loops
out = {'tried': {}}
def look(dev):
    t = sh('mdadm', '--examine', dev)[1]
    n = lambda w: int(re.search(w + r'\D*(\d+)', t)[1])
    return {'data': n('Data Offset :'), 'map': n('Internal Bitmap :'), 'list': int(re.search(r'Bad Block Log :.*offset (\d+)', t)[1]), 'marked': 'bad blocks present' in t}
try:
    sh('mdadm', '--create', '/dev/md9', '--run', '--metadata=1.2', '--level=1', '--raid-devices=2', '--bitmap=internal', good, 'missing')
    md = '/sys/block/md9/md/'
    with open(md + 'dev-' + good[5:] + '/bad_blocks', 'w') as f: f.write('8000 8')
    for _ in range(20):
        sh('dd', 'if=/dev/zero', 'of=/dev/md9', 'bs=4k', 'count=1', 'oflag=direct')
        time.sleep(1)
        out['good'] = look(good)
        if out['good']['marked']: break
    ways = {'zeros': bytes(8), 'text': b'old data', 'an old list': (4000 << 10 | 8).to_bytes(8, 'little'), 'ones': b'\xff' * 8}
    for name, what in ways.items():
        with open(new, 'r+b') as f:
            f.write(bytes(8192) + what * ((out['good']['data'] * 512 - 8192) // 8))
            f.flush(); os.fsync(f.fileno())
        code, said = sh('mdadm', '/dev/md9', '--add', new, ok=True)
        r = out['tried'][name] = {'taken': code == 0, 'said': said}
        if code == 0:
            r['places'] = open(md + 'dev-' + new[5:] + '/bad_blocks').read().split('\n')[:4]
            r['new'], r['busy'] = look(new), alone(new)
            sh('mdadm', '--wait', '/dev/md9', ok=True)
            r['after'] = open(md + 'dev-' + new[5:] + '/bad_blocks').read().split('\n')[:4]
            sh('mdadm', '/dev/md9', '--fail', new)
            time.sleep(1)
            sh('mdadm', '/dev/md9', '--remove', new)
    out['system'] = [alone('/dev/' + d[4:]) for d in os.listdir('/sys/block/md0/md') if d.startswith('dev-')]
finally:
    sh('mdadm', '--stop', '/dev/md9', ok=True)
    for l in loops: sh('losetup', '-d', l, ok=True)
print(json.dumps(out))"""


def lists(m):
    """What happens to a new half when the good one has bad places written down, by what there was in the new one, without the service."""
    m.says(f"cat >/root/list.py <<'E'\n{LIST}\nE")
    o = json.loads(m.says("python3 /root/list.py", 300).splitlines()[-1])
    print("     ", json.dumps(o), flush=True)
    tried, good = o["tried"], o["good"]
    check(good["marked"], m.name, "bad places are written down in the good half", good)
    check(not tried["zeros"]["taken"] and "Invalid argument" in tried["zeros"]["said"], m.name, "without an empty list the new one is refused", tried["zeros"])
    check(tried["ones"]["taken"], m.name, "with it, it is taken", tried["ones"])
    news = [r["new"] for r in tried.values() if r["taken"]] + [good]
    check(all(n["data"] == good["data"] and 16 <= n["list"] + 8 <= n["data"] for n in news), m.name, "the data begin in the same place in both, and the list is before them", news)
    check(set(o["system"]) == {"EBUSY"} and tried["ones"].get("busy") == "EBUSY", m.name, "a half in use cannot be opened to write that", o["system"])


def bad():
    made = pair("bad", "uefi", "scsi", "scsi")
    if not made:
        return
    disks, vars_ = made
    mark = secrets.token_hex(8)
    with node("bad-before", disks, "uefi", vars_) as m:
        if not m.comes("it starts with both"):
            return
        lists(m)
        m.until_safe()
        m.says(f"""python3 -c "
f = open('/var/lib/oxhive/marked', 'wb')
for n in range(16384): f.write(('{mark}-%06d-' % n).encode().ljust(4096, b'x'))
f.flush(); import os; os.fsync(f.fileno())" """, 200)
        sum_ = m.says("sha256sum </var/lib/oxhive/marked").split()[0]
        m.off()
    at = where(disks[0][0], f"{mark}-{8000:06d}-")
    broken = lambda at: ((at, t.WHOLE), (4096, "error"), (SET - at - 4096, "linear {0} " + str((at + 4096) // 512)))
    first = t.Made("mirror-bad", disks[0][0], *broken(at))
    now = [(first.path, "DISK1", "scsi"), disks[1]]
    with node("bad-both", now, "uefi", vars_) as m:
        if m.comes("it starts with a sector of one that cannot be read"):
            for _ in range(4):
                check(has(m, "marked", sum_), m.name, "the file is read whole, from the other one")
            how, says, s = m.how()
            print("     ", how, says, flush=True)
            m.off()
    # Alone: what was in that place is nowhere else.
    new = t.disk("bad-new")
    # The other one may have been let go meanwhile, so the new one is filled from a copy of now.
    with node("bad-alone", [now[0]], "uefi", vars_, order=False) as m:
        if not m.comes("it starts with that one alone"):
            return
        m.begins_machine()
        m.connects(new, "NEW00001")
        s, v = m.put("NEW00001")
        check(s == 204, m.name, "a new one is put", v)
        m.api("POST", "/drives/mirror/pace", {"fast": True})
        s = m.filled()
        lost = [h["lost"] for h in s["halves"] if h["serial"] == "NEW00001"]
        check(s["change"]["step"] == "done" and lost == [8], m.name, "everything else is copied, and it is known what is lost", json.dumps(s["change"]), lost)
        a = m.alert("lost")
        check(a and a["critical"], m.name, "it is told", a and a["detail"])
        check(m.on(), m.name, "the machine is still on")
        n = m.says("""python3 -c "
f, bad = open('/var/lib/oxhive/marked', 'rb', buffering=0), []
for n in range(16384):
    f.seek(n * 4096)
    try: ok = f.read(4096).startswith(('%s-%%06d-' %% n).encode())
    except OSError: ok = False
    if not ok: bad.append(n)
print(bad)" """ % mark, 200)
        check(n == "[8000]", m.name, "only that place is lost, and it gives an error instead of something else", n)
        # The one that fails is changed too. Now the good one has bad places written down.
        m.connects(t.disk("bad-second"), "NEW00002")
        s, v = m.put("NEW00002", old=next(h["id"] for h in m.seen()["halves"] if h["serial"] == "DISK1"))
        check(s == 204, m.name, "the one that fails is changed for another", v)
        m.api("POST", "/drives/mirror/pace", {"fast": True})
        s = m.filled()
        check(s["change"]["step"] == "done" and sorted(h["serial"] for h in s["halves"] if h["how"] == "good") == ["NEW00001", "NEW00002"], m.name, "although bad places are written down", json.dumps(s["change"]))
        m.off()
    first.gone()


def second():
    for firmware in ("bios", "secure"):
        name = f"second-{firmware}"
        d, new = t.disk(name), t.disk(name + "-new", 25 * GIB)
        if not t.installs(name, [(d, "DISK1", "scsi")], firmware, more=t.as_root()):
            continue
        vars_ = d + ".vars"
        with node(f"{name}-on", [(d, "DISK1", "scsi")], firmware, vars_) as m:
            if not m.comes("it starts with its only drive"):
                continue
            s = m.seen()
            check(s["places"] == 1 and not s["says"], m.name, "with one drive nothing is wrong", s["says"])
            m.begins_machine()
            kept = writes(m, "one", 100)
            m.connects(new, "NEW00001")
            stream(m)
            s, v = m.put("NEW00001")
            check(s == 204, m.name, "the second one is put from the page", v)
            m.api("POST", "/drives/mirror/pace", {"fast": True})
            s = m.filled()
            check(s["safe"] and s["places"] == 2 and s["change"]["step"] == "done", m.name, "it is a mirror", json.dumps(s["change"]), s["says"])
            check(m.on(), m.name, "the machine did not notice")
            stream_is(m, "what was written meanwhile is right")
            good, said = start_is_whole(m)
            check(good, m.name, "both have the same to start with", said)
            same(m)
            m.off()
        for x in ((new, "NEW00001", "sata"), (d, "DISK1", "sata")):
            start_with(f"{name}-only-{x[1]}", [x], firmware, vars_, [("one", kept)])
        for f in (d, new):
            os.remove(f)


def packages():
    """The kernel and the loaders change as whoever has the node would do it."""
    made = pair("packages", "secure")
    if not made:
        return
    disks, vars_ = made
    with node("packages-on", disks, "secure", vars_) as m:
        if not m.comes("it starts with both"):
            return
        run = lambda c, s=60: m.run("export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8; " + c, s)
        run("echo 'DPkg::Lock::Timeout \"600\";' >/etc/apt/apt.conf.d/00trial")
        if not check(wait(lambda: run("apt-get -qq update", 200)[0] == 0, 300, 5), m.name, "the lists of packages come"):
            return
        code, said = run("apt-get -qy -o Dpkg::Options::=--force-confold dist-upgrade", 1500)
        check(code == 0, m.name, "everything is updated", *([] if code == 0 else [said[-1500:]]))
        code, said = run("apt-get -qy install --reinstall shim-signed grub-efi-amd64-signed linux-image-$(uname -r)", 900)
        check(code == 0, m.name, "the kernel and the loaders are installed again", *([] if code == 0 else [said[-1500:]]))
        good, said = start_is_whole(m)
        check(good, m.name, "both drives have it, with nobody asking for it", said)
        # Without touching the drives by hand: the trigger of a package does it.
        run("echo 'GRUB_CMDLINE_LINUX=\"$GRUB_CMDLINE_LINUX trial=1\"' >>/etc/default/grub.d/oxhive.cfg; update-initramfs -u", 300)
        good, said = start_is_whole(m)
        check(good, m.name, "and another start of the system", said)
        newest = run("ls -v /boot/vmlinuz-* | tail -1")[1].split("vmlinuz-")[-1]
        m.off()
    for d in disks:
        with node(f"packages-only-{d[1]}", [d], "secure", vars_, order=False) as m:
            if m.comes("it starts alone"):
                check(m.says("uname -r") == newest and "trial=1" in m.says("cat /proc/cmdline"), m.name, "with the kernel that came")
                m.off()


def differs():
    made = pair("differs", "uefi")
    if not made:
        return
    disks, vars_ = made
    mark = secrets.token_hex(16)
    with node("differs-before", disks, "uefi", vars_) as m:
        if not m.comes("it starts with both"):
            return
        m.until_safe()
        m.says(f"python3 -c \"open('/var/lib/oxhive/marked','w').write('{mark}'.ljust(4096))\"; sync")
        m.off()
    at = where(disks[1][0], mark)
    with open(disks[1][0], "r+b") as f:
        f.seek(at)
        f.write(b"another thing".ljust(4096))
    with only_start(disks[1][0]) as at_:
        whole = loaders(at_)
    # And the partition that it starts from.
    loop = sh("losetup", "--find", "--show", "-P", disks[1][0])
    sh("udevadm", "settle")
    os.makedirs(f"{t.WORK}/mnt-only", exist_ok=True)
    sh("mount", f"{loop}p2", f"{t.WORK}/mnt-only")
    with open(f"{t.WORK}/mnt-only/EFI/BOOT/BOOTX64.EFI", "r+b") as f:
        f.seek(5000)
        f.write(b"broken")
    sh("umount", f"{t.WORK}/mnt-only")
    sh("losetup", "-d", loop)
    with only_start(disks[1][0]) as at_:
        broken = loaders(at_)
    with node("differs-on", disks, "uefi", vars_) as m:
        if not m.comes("it starts"):
            return
        # The service looks at all of it when the node starts.
        check(wait(lambda: start_is_whole(m)[0], 120, 5), m.name, "a file to start with that was damaged is written again by itself", start_is_whole(m)[1])
        m.until_safe()
        m.api("POST", "/drives/mirror/pace", {"fast": True})
        m.api("POST", "/drives/mirror/check", {"on": True})
        s = wait(lambda: (x := m.mirror())["check"]["found"] and not x["work"] and x, 1200, 3) or m.mirror()
        check(s["check"]["found"] > 0, m.name, "that they are not the same is found", s["check"])
        a = m.alert("differs")
        check(a and not a["critical"], m.name, "and told", a and a["detail"])
        s, v = m.api("POST", "/drives/mirror/even", {})
        check(s == 204, m.name, "they are made the same", v)
        time.sleep(3)
        wait(lambda: not m.mirror()["work"], 1200, 3)
        same(m)
        check(m.alert("differs", there=False), m.name, "the alert ends")
        m.off()
    sums = []
    for d in disks:
        with only_start(d[0]) as at:
            sums.append(loaders(at))
    check(sums[0] == sums[1] == whole != broken, "differs", "the loaders of both are those of before")


CASES = {f: (lambda f=f: each_alone(f)) for f in ("bios", "uefi", "secure")} | {"kinds": kinds, "pulled": pulled, "cut": cut, "start": start, "replace": replace, "page": page, "apart": apart, "busy": busy, "bad": bad, "second": second, "packages": packages, "differs": differs}

if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for x in ("--image", "--hash-with", "--work"):
        p.add_argument(x, required=True)
    p.add_argument("cases", nargs="+", choices=CASES)
    a = p.parse_args()
    t.prepare(a.image, a.hash_with, a.work)
    t.everything(a.cases, CASES)
